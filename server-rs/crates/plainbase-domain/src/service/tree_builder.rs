//! Port of `server/src/main/kotlin/com/plainbase/domain/service/TreeBuilder.kt`.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::hash::Hash;

use indexmap::IndexMap;

use crate::content::{ContentFolder, DiagramAsset, PercentCoding, TreePath};
use crate::kt;
use crate::page::{IndexedPage, PageId, PageIndex};
use crate::root::RootName;
use crate::service::CanonicalUrlBuilder;

/// A node of the nav tree (the `/api/v1/tree` shape; the HTTP layer maps it to DTOs).
///
/// Page nodes carry [`Page::url`]: the canonical path URL, `None` for a slug-collision loser (the UI
/// links those via `/p/{root}/{id}`). Folder nodes carry [`Folder::url`]: the folder's `/{root}` URL
/// prefix, where the SPA renders the folder landing view (ADR-0003); `None` for a collision-loser
/// subtree.
/// Folder [`Folder::title`] is the configured folder label, else the `_folder.yaml` title, else `None` (the UI
/// falls back to [`Folder::name`]); the root folder is the synthetic node with empty name and `None` path.
///
/// Folder [`Folder::description`] is the `_folder.yaml` plaintext summary (else `None`);
/// [`Folder::page_count`] is the count of DIRECT child pages only (not recursive descendants). Page
/// [`Page::updated`] is the **editorial** frontmatter `updated` date, validated to `YYYY-MM-DD` (else
/// `None`), NOT a filesystem/Git last-modified (that arrives as a distinct field).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TreeNode {
    Folder(Folder),
    Page(Page),
    Diagram(Diagram),
}

/// A folder node. Kotlin `TreeNode.Folder`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Folder {
    pub name: String,
    pub title: Option<String>,
    /// The `_folder.yaml` plaintext summary surfaced on the landing card; `None` when absent/blank.
    pub description: Option<String>,
    /// The folder's content path; `None` only for the synthetic root node.
    pub path: Option<TreePath>,
    /// The folder's `/{root}` URL prefix on the wire (encoded like page urls); `None` for a collision-loser
    /// subtree.
    pub url: Option<String>,
    /// Count of DIRECT child pages only (not recursive); drives the landing card's `path/ · N pages` meta.
    pub page_count: usize,
    pub children: Vec<TreeNode>,
}

/// A page node. Kotlin `TreeNode.Page`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Page {
    pub id: PageId,
    pub title: String,
    pub slug: String,
    pub path: TreePath,
    pub url: Option<String>,
    pub status: String,
    /// The editorial frontmatter `updated` date, validated `YYYY-MM-DD` (else `None`); NOT Git last-modified.
    pub updated: Option<String>,
}

/// A standalone Mermaid diagram leaf. Kotlin `TreeNode.Diagram`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Diagram {
    pub title: String,
    pub path: TreePath,
    pub url: String,
    pub source_url: String,
}

/// Builds the nav tree from a [`PageIndex`] snapshot, per these rules:
///  - **ordering (documented, not frozen):** within a folder, children sort by (`_folder.yaml` `order` if
///    present else MAX, then lowercased title-or-name compared by code point: locale independent, no ICU
///    collation). Pages have no order key.
///  - `index.md` is an ordinary child page (no folder-attachment special case).
///  - all pages appear regardless of `status` (`active` default; filtering arrives with auth);
///  - folders with no pages or browser-addressable diagrams anywhere beneath are omitted.
///
/// Pure and deterministic over the snapshot; the HTTP layer memoizes the tree JSON per snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TreeBuilder;

impl TreeBuilder {
    /// One root's tree. Kotlin's `folderLabels` defaults to an empty map; callers without labels pass an
    /// empty `IndexMap`.
    pub fn build(
        index: &PageIndex,
        root: &RootName,
        folder_labels: &IndexMap<String, String>,
    ) -> Folder {
        // One root's tree (the section accessor is total, so an unknown root yields the empty tree); the
        // per-root wire entry wrapping is TreeJsonCache's.
        let section = index.section(root);
        // hazard 3: Kotlin's three `groupBy` maps are LinkedHashMaps, but `childrenOf` only looks them up by
        // parent, so the order of the groups is never observed. The order inside each group is: it is the
        // input order (`section.pages`, the IndexSet order of `section.assets`, `section.folders`), which
        // decides ties in the stable sort, and each `Vec` keeps it.
        let lookups = Lookups {
            root,
            pages_by_parent: group_by(section.pages.iter().map(|it| &**it), |it| it.path.parent()),
            diagrams_by_parent: group_by(
                section
                    .assets
                    .iter()
                    .filter(|it| DiagramAsset::is_browser_addressable(it)),
                |it| it.parent(),
            ),
            folders_by_parent: group_by(&section.folders, |it| it.path.parent()),
            folder_urls: CanonicalUrlBuilder::folder_url_paths(&section.folders),
            folder_labels,
        };
        let children = lookups.children_of(None);
        Folder {
            name: String::new(),
            title: None,
            description: None,
            path: None,
            // The synthetic root folder's URL prefix is the bare root landing (ADR-0011 D3).
            url: Some(format!("/{}", root.value())),
            page_count: count_pages(&children),
            children,
        }
    }
}

/// The per-build lookups Kotlin passes to `childrenOf` as arguments.
struct Lookups<'a> {
    root: &'a RootName,
    pages_by_parent: HashMap<Option<TreePath>, Vec<&'a IndexedPage>>,
    diagrams_by_parent: HashMap<Option<TreePath>, Vec<&'a TreePath>>,
    folders_by_parent: HashMap<Option<TreePath>, Vec<&'a ContentFolder>>,
    folder_urls: IndexMap<TreePath, Option<TreePath>>,
    folder_labels: &'a IndexMap<String, String>,
}

impl Lookups<'_> {
    fn children_of(&self, dir: Option<&TreePath>) -> Vec<TreeNode> {
        let dir = dir.cloned();
        let folders = self
            .folders_by_parent
            .get(&dir)
            .into_iter()
            .flatten()
            .filter_map(|folder| {
                let children = self.children_of(Some(&folder.path));
                if children.is_empty() {
                    return None; // no navigable content anywhere beneath -> omitted
                }
                let configured_title = self.folder_labels.get(folder.path.value().as_str());
                let meta_title = folder.meta.as_ref().and_then(|it| it.title.as_ref());
                // hazard 11: Kotlin's `getValue` throws NoSuchElementException for a missing key. It cannot
                // here: `folder_urls` is built from every path of `section.folders`, and this loop only visits
                // entries of that same list.
                let url_path = self
                    .folder_urls
                    .get(&folder.path)
                    .unwrap_or_else(|| panic!("Key {} is missing in the map.", folder.path));
                Some(Sortable {
                    order: folder.meta.as_ref().and_then(|it| it.order),
                    sort_title: configured_title
                        .or(meta_title)
                        .cloned()
                        .unwrap_or_else(|| folder.path.name().to_owned()),
                    node: TreeNode::Folder(Folder {
                        name: folder.path.name().to_owned(),
                        title: configured_title.or(meta_title).cloned(),
                        description: folder.meta.as_ref().and_then(|it| it.description.clone()),
                        path: Some(folder.path.clone()),
                        url: url_path.as_ref().map(|it| {
                            format!(
                                "/{}/{}",
                                self.root.value(),
                                PercentCoding::encode_path(&it.value())
                            )
                        }),
                        page_count: count_pages(&children), // DIRECT child pages only
                        children,
                    }),
                })
            });
        let pages = self
            .pages_by_parent
            .get(&dir)
            .into_iter()
            .flatten()
            .map(|page| Sortable {
                order: None, // pages have no order key
                sort_title: page.title.clone(),
                node: TreeNode::Page(Page {
                    id: page.id,
                    title: page.title.clone(),
                    slug: page.slug.clone(),
                    path: page.path.clone(),
                    url: page.url(),
                    status: page
                        .frontmatter
                        .scalar("status")
                        .unwrap_or("active")
                        .to_owned(),
                    // ISO YYYY-MM-DD or None
                    updated: validated_updated(page.frontmatter.scalar("updated")),
                }),
            });
        let diagrams = self
            .diagrams_by_parent
            .get(&dir)
            .into_iter()
            .flatten()
            .map(|path| Sortable {
                order: None,
                sort_title: path.name().to_owned(),
                node: TreeNode::Diagram(Diagram {
                    title: path.name().to_owned(),
                    path: (*path).clone(),
                    url: DiagramAsset::browser_url(self.root, path),
                    source_url: DiagramAsset::source_url(self.root, path),
                }),
            });
        let mut sortables: Vec<Sortable> = folders.chain(pages).chain(diagrams).collect();
        // hazard 2: Kotlin's `sortedWith` is a stable sort (TimSort), and `sort_by` is stable too, so equal
        // keys keep the folders, pages, diagrams concatenation order and each group's input order.
        sortables.sort_by(ordering);
        sortables.into_iter().map(|it| it.node).collect()
    }
}

/// Kotlin `groupBy`: each key's values in input order.
fn group_by<T, K: Hash + Eq>(
    items: impl IntoIterator<Item = T>,
    key: impl Fn(&T) -> K,
) -> HashMap<K, Vec<T>> {
    let mut groups: HashMap<K, Vec<T>> = HashMap::new();
    for item in items {
        groups.entry(key(&item)).or_default().push(item);
    }
    groups
}

fn count_pages(children: &[TreeNode]) -> usize {
    children
        .iter()
        .filter(|it| matches!(it, TreeNode::Page(_)))
        .count()
}

/// Fixed-width `YYYY-MM-DD` shape gate: pins the contract width before the calendar check (Kotlin's
/// `LocalDate.parse`, which on its own would accept expanded/signed ISO years like `+12020-08-30`).
// hazard 7: Kotlin's `Regex("""\d{4}-\d{2}-\d{2}""").matches` is a whole-string match, and Java's `\d` without
// UNICODE_CHARACTER_CLASS is ASCII 0-9 only. So it accepts exactly ten ASCII bytes with `-` at 4 and 7 and
// digits elsewhere, as this does; a trailing line terminator fails, because `Matcher.matches` allows none.
fn is_iso_date(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() == 10
        && bytes.iter().enumerate().all(|(at, byte)| {
            if at == 4 || at == 7 {
                *byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        })
}

/// The frontmatter `updated` scalar, accepted only as a fixed-width ISO `YYYY-MM-DD` calendar date, else
/// `None`. Editorial (author-declared), validated server-side so a malformed value never reaches the UI date
/// element. Two gates: the [`is_iso_date`] shape gate pins the exact `YYYY-MM-DD` width (it rejects the
/// expanded/signed years `LocalDate.parse` accepts on its own, `+12020-08-30` and `-2026-01-01`, which would
/// otherwise round-trip through `toString()` and break the documented contract), and the calendar check
/// then rejects an impossible date (`2026-02-30`) the shape gate lets through. Git last-modified is a
/// DISTINCT field, never a repoint.
fn validated_updated(raw: Option<&str>) -> Option<String> {
    let raw = raw.filter(|it| is_iso_date(it))?;
    // hazard 8: the shape gate leaves only ASCII digits in each field, so `str::parse` never meets the `+`
    // it would accept.
    let field = |from: usize, to: usize| raw[from..to].parse::<u16>().ok();
    // hazard 11: Kotlin's `runCatching` turns every `LocalDate.parse` throw into null. Past the shape gate the
    // only throw left is an impossible month or day; `from_calendar_date` refuses the same dates (proleptic
    // Gregorian, years 0000 to 9999 all in range) and the refusal becomes `None` here.
    let month = time::Month::try_from(u8::try_from(field(5, 7)?).ok()?).ok()?;
    let day = u8::try_from(field(8, 10)?).ok()?;
    let date = time::Date::from_calendar_date(i32::from(field(0, 4)?), month, day).ok()?;
    // Kotlin's `LocalDate.toString()`: a year from 0 to 9999 prints as four digits, so this gives back `raw`.
    Some(format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    ))
}

/// A node with its sort keys. Kotlin `TreeBuilder.Sortable`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Sortable {
    order: Option<i32>,
    sort_title: String,
    node: TreeNode,
}

/// Kotlin `ORDERING`: the `order` key, then the lowercased sort title by code point.
fn ordering(a: &Sortable, b: &Sortable) -> Ordering {
    // hazard 14: Kotlin compares `it.order ?: Int.MAX_VALUE` with `Int.compareTo`, so an absent order sorts
    // last and ties with an explicit `order: 2147483647`. Comparing the `Option` itself would put `None` first.
    // Nothing is subtracted, so nothing overflows.
    let order = |it: &Sortable| it.order.unwrap_or(i32::MAX);
    order(a).cmp(&order(b)).then_with(|| {
        // hazard 2: the title tie-break is `compareCodePoints`, not `String.compareTo` (`kt::cmp_utf16`) and
        // not `RawByteOrder`.
        // hazard 4: Kotlin's `lowercase()` is the JDK's `toLowerCase(Locale.ROOT)`, which `kt::lowercase`
        // reproduces, final sigma included; `str::to_lowercase` follows the toolchain's Unicode version and
        // Unicode's Final_Sigma rule instead.
        compare_code_points(&kt::lowercase(&a.sort_title), &kt::lowercase(&b.sort_title))
    })
}

/// Code-point comparison, not UTF-16 unit comparison: a `String.compareTo` would sort every supplementary
/// character before the BMP code points U+E000..U+FFFF (its surrogate units sort below them); the documented
/// collation says code points.
// hazard 1: Kotlin walks both strings by UTF-16 index with `codePointAt` and `charCount`; the indices stay
// inside the function. `chars()` visits the same code points.
// hazard 2: Kotlin returns `ca.compareTo(cb)` at the first differing code point, as `Iterator::cmp` does. When
// the loop ends, both indices sit after the same equal code points (`i == j`) and one string is exhausted, so
// comparing the remaining UTF-16 lengths sorts a proper prefix first and equal strings as equal, which is
// also what `Iterator::cmp` does. The one input where `codePointAt` differs, a lone surrogate, cannot occur
// in a `str`.
fn compare_code_points(a: &str, b: &str) -> Ordering {
    a.chars().cmp(b.chars())
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use super::*;
    use crate::content::FolderMeta;
    use crate::page::{
        Detection, Frontmatter, FrontmatterBlock, FrontmatterValue, RootSection, Scalar, StringList,
    };
    use crate::service::PageInput;

    // Non-ASCII literals use \u escapes so an editor cannot silently re-normalize them.

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn id(n: u128) -> PageId {
        PageId::of_uuid(uuid::Uuid::from_u128(
            0x0197_a3f2_8c4d_7e91_b3a2_0000_0000_0000 + n,
        ))
    }

    fn scalar(value: &str) -> FrontmatterValue {
        FrontmatterValue::Scalar(Scalar {
            value: value.to_owned(),
        })
    }

    fn list(values: &[&str]) -> FrontmatterValue {
        FrontmatterValue::StringList(StringList {
            values: values.iter().map(|it| (*it).to_owned()).collect(),
        })
    }

    fn frontmatter(entries: &[(&str, FrontmatterValue)]) -> Frontmatter {
        Frontmatter {
            values: entries
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone()))
                .collect(),
        }
    }

    fn folder(raw: &str, meta: Option<FolderMeta>) -> ContentFolder {
        ContentFolder {
            meta,
            ..ContentFolder::new(path(raw))
        }
    }

    fn meta(title: Option<&str>, order: Option<i32>) -> Option<FolderMeta> {
        Some(FolderMeta {
            title: title.map(str::to_owned),
            order,
            ..FolderMeta::default()
        })
    }

    fn indexed(
        n: u128,
        raw: &str,
        title: &str,
        slug: &str,
        url_path: Option<&str>,
        frontmatter: Frontmatter,
    ) -> Arc<IndexedPage> {
        Arc::new(IndexedPage {
            id: id(n),
            root: RootName::PRIMARY,
            path: path(raw),
            slug: slug.to_owned(),
            url_path: url_path.map(path),
            title: title.to_owned(),
            frontmatter,
            materialized: false,
            markdown: String::new(),
            content_hash: String::new(),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        })
    }

    fn index_of(
        pages: Vec<Arc<IndexedPage>>,
        folders: Vec<ContentFolder>,
        assets: &[&str],
    ) -> PageIndex {
        PageIndex::new(vec![RootSection {
            root: RootName::PRIMARY,
            pages,
            folders,
            assets: assets.iter().map(|it| path(it)).collect(),
        }])
        .unwrap()
    }

    /// A page as the index builder sees it: its path, title and frontmatter.
    struct Source {
        path: TreePath,
        title: String,
        frontmatter: Frontmatter,
    }

    fn source(raw: &str, title: &str, frontmatter: Frontmatter) -> Source {
        Source {
            path: path(raw),
            title: title.to_owned(),
            frontmatter,
        }
    }

    /// The index the builder publishes for these sources: slugs and URL paths from `CanonicalUrlBuilder`, the
    /// frontmatter `slug` as the override, the path name as the raw name, ids in source order.
    fn built(sources: Vec<Source>, folders: Vec<ContentFolder>, assets: &[&str]) -> PageIndex {
        let inputs: Vec<PageInput> = sources
            .iter()
            .map(|it| PageInput {
                path: it.path.clone(),
                raw_name: it.path.name().to_owned(),
                slug_override: it.frontmatter.scalar("slug").map(str::to_owned),
            })
            .collect();
        let urls = CanonicalUrlBuilder::build(&RootName::PRIMARY, &inputs, &folders);
        let pages = sources
            .into_iter()
            .zip(1..)
            .map(|(it, n)| {
                let assignment = &urls.by_page[&it.path];
                Arc::new(IndexedPage {
                    id: id(n),
                    root: RootName::PRIMARY,
                    slug: assignment.slug.clone(),
                    url_path: assignment.url_path.clone(),
                    title: it.title,
                    frontmatter: it.frontmatter,
                    path: it.path,
                    materialized: false,
                    markdown: String::new(),
                    content_hash: String::new(),
                    commit: None,
                    html: String::new(),
                    headings: Vec::new(),
                    links: Vec::new(),
                    sections: Vec::new(),
                })
            })
            .collect();
        index_of(pages, folders, assets)
    }

    fn tree(index: &PageIndex) -> Folder {
        TreeBuilder::build(index, &RootName::PRIMARY, &IndexMap::new())
    }

    fn folders_of(node: &Folder) -> Vec<&Folder> {
        node.children
            .iter()
            .filter_map(|it| match it {
                TreeNode::Folder(folder) => Some(folder),
                _ => None,
            })
            .collect()
    }

    fn pages_of(node: &Folder) -> Vec<&Page> {
        node.children
            .iter()
            .filter_map(|it| match it {
                TreeNode::Page(page) => Some(page),
                _ => None,
            })
            .collect()
    }

    fn diagrams_of(node: &Folder) -> Vec<&Diagram> {
        node.children
            .iter()
            .filter_map(|it| match it {
                TreeNode::Diagram(diagram) => Some(diagram),
                _ => None,
            })
            .collect()
    }

    fn child_folder<'a>(node: &'a Folder, name: &str) -> &'a Folder {
        let matches: Vec<&Folder> = folders_of(node)
            .into_iter()
            .filter(|it| it.name == name)
            .collect();
        assert_eq!(matches.len(), 1, "exactly one folder named {name:?}");
        matches[0]
    }

    fn page_named<'a>(node: &'a Folder, name: &str) -> &'a Page {
        let matches: Vec<&Page> = pages_of(node)
            .into_iter()
            .filter(|it| it.path.name() == name)
            .collect();
        assert_eq!(matches.len(), 1, "exactly one page named {name:?}");
        matches[0]
    }

    /// TreeBuilderTest's `nameOf`.
    fn name_of(node: &TreeNode) -> String {
        match node {
            TreeNode::Folder(folder) => folder.name.clone(),
            TreeNode::Page(page) => page.path.name().to_owned(),
            TreeNode::Diagram(diagram) => diagram.path.name().to_owned(),
        }
    }

    // ---- the demo-docs fixture ----

    fn repo_path(relative: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../..")
            .join(relative)
    }

    /// The fixture as the index builder sees it: every directory a folder (with its `_folder.yaml`), every `.md`
    /// file a page, every other file an asset. Entries are visited in name order.
    fn scan(
        dir: &Path,
        parent: Option<&TreePath>,
        sources: &mut Vec<Source>,
        folders: &mut Vec<ContentFolder>,
        assets: &mut Vec<String>,
    ) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|it| it.unwrap())
            .collect();
        entries.sort_by_key(|it| it.file_name());
        for entry in entries {
            let raw_name = entry.file_name().into_string().unwrap();
            let path = TreePath::child_of(parent, &raw_name).unwrap();
            if entry.file_type().unwrap().is_dir() {
                let meta = std::fs::read_to_string(entry.path().join("_folder.yaml"))
                    .ok()
                    .map(|body| FolderMeta::parse(&body, FolderMeta::DEFAULT_SOURCE));
                folders.push(ContentFolder {
                    path: path.clone(),
                    raw_name,
                    meta,
                });
                scan(&entry.path(), Some(&path), sources, folders, assets);
            } else if raw_name.ends_with(".md") {
                let stem = raw_name.strip_suffix(".md").unwrap();
                let (title, frontmatter) = read_page(&std::fs::read(entry.path()).unwrap(), stem);
                sources.push(Source {
                    path,
                    title,
                    frontmatter,
                });
            } else if raw_name != "_folder.yaml" {
                assets.push(path.value());
            }
        }
    }

    /// A stand-in for the frontmatter reader and the renderer's H1, which are not ported: the plain `key: value`
    /// lines of the block for the four keys the tree and the URL builder read, and the title from frontmatter
    /// `title`, then the first `# ` line, then the file stem. The fixture's values are all plain scalars.
    fn read_page(bytes: &[u8], stem: &str) -> (String, Frontmatter) {
        let detection = FrontmatterBlock::detect(bytes);
        let mut values = IndexMap::new();
        if let Detection::Present(block) = detection {
            let inner = std::str::from_utf8(&bytes[block.inner_start..block.inner_end]).unwrap();
            for line in kt::lines(inner) {
                for key in ["title", "slug", "status", "updated"] {
                    if let Some(value) = line.strip_prefix(key).and_then(|it| it.strip_prefix(':'))
                    {
                        values.insert(key.to_owned(), scalar(kt::trim(value)));
                    }
                }
            }
        }
        let frontmatter = Frontmatter { values };
        let body = std::str::from_utf8(&bytes[detection.body_start()..]).unwrap();
        let title = frontmatter
            .scalar("title")
            .map(str::to_owned)
            .or_else(|| {
                kt::lines(body)
                    .find_map(|line| line.strip_prefix("# "))
                    .map(|it| kt::trim(it).to_owned())
            })
            .unwrap_or_else(|| stem.to_owned());
        (title, frontmatter)
    }

    fn demo_docs() -> PageIndex {
        let mut sources = Vec::new();
        let mut folders = Vec::new();
        let mut assets = Vec::new();
        scan(
            &repo_path("fixtures/demo-docs"),
            None,
            &mut sources,
            &mut folders,
            &mut assets,
        );
        let assets: Vec<&str> = assets.iter().map(String::as_str).collect();
        built(sources, folders, &assets)
    }

    fn quoted(value: Option<&str>) -> String {
        value.map_or("-".to_owned(), |it| format!("'{it}'"))
    }

    /// TreeBuilderTest's `shapeDump`: every node with its field values, children as blocks sorted by Kotlin's
    /// `sorted()` (`String.compareTo`, UTF-16 order), so the golden never asserts collation.
    fn shape_dump(node: &TreeNode, indent: &str) -> String {
        match node {
            TreeNode::Folder(folder) => {
                let line = format!(
                    "{indent}folder name='{}' title={} description={} path={} url={} pageCount={}",
                    folder.name,
                    quoted(folder.title.as_deref()),
                    quoted(folder.description.as_deref()),
                    quoted(folder.path.as_ref().map(TreePath::value).as_deref()),
                    quoted(folder.url.as_deref()),
                    folder.page_count
                );
                let mut children: Vec<String> = folder
                    .children
                    .iter()
                    .map(|it| shape_dump(it, &format!("{indent}  ")))
                    .collect();
                children.sort_by(|a, b| kt::cmp_utf16(a, b));
                std::iter::once(line)
                    .chain(children)
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            TreeNode::Page(page) => format!(
                "{indent}page path='{}' title='{}' slug='{}' url={} status='{}' updated={}",
                page.path,
                page.title,
                page.slug,
                quoted(page.url.as_deref()),
                page.status,
                quoted(page.updated.as_deref())
            ),
            TreeNode::Diagram(diagram) => format!(
                "{indent}diagram path='{}' title='{}' url={} sourceUrl={}",
                diagram.path,
                diagram.title,
                quoted(Some(&diagram.url)),
                quoted(Some(&diagram.source_url))
            ),
        }
    }

    // ---- TreeBuilderTest's assertions over the scanned fixture ----

    #[test]
    fn the_demo_docs_tree_matches_the_tree_shape_golden() {
        // The scan stands in for IndexHarness; the golden and its normalization are TreeBuilderTest's.
        let golden =
            std::fs::read_to_string(repo_path("server/src/test/resources/golden/tree-shape.txt"))
                .unwrap();
        let expected = kt::lines(&golden)
            .filter(|it| !it.starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        let root = TreeNode::Folder(tree(&demo_docs()));
        assert_eq!(kt::trim(&shape_dump(&root, "")), kt::trim(&expected));
    }

    #[test]
    fn the_demo_docs_root_orders_guides_then_api_then_the_rest_by_lowercased_title() {
        let root = tree(&demo_docs());
        let names: Vec<String> = root.children.iter().map(name_of).collect();
        assert_eq!(
            names,
            [
                "guides",    // _folder.yaml order=1
                "api",       // _folder.yaml order=2
                "README.md", // no order key -> by title: 'about this tree'
                "changelog",
                "infra",
                "notes",
                "scratch",
                "team",
                "index.md", // 'welcome to demo docs' sorts last
            ]
        );
    }

    #[test]
    fn the_demo_docs_walk_matches_the_rest_tree_order_golden() {
        // RestGoldenTest's pre-order walk, with the wire's "" for the root's null path.
        fn walk(node: &TreeNode, out: &mut Vec<String>) {
            match node {
                TreeNode::Folder(folder) => {
                    out.push(format!(
                        "folder:{}",
                        folder
                            .path
                            .as_ref()
                            .map(TreePath::value)
                            .unwrap_or_default()
                    ));
                    for child in &folder.children {
                        walk(child, out);
                    }
                }
                TreeNode::Page(page) => out.push(format!("page:{}", page.path)),
                TreeNode::Diagram(diagram) => out.push(format!("diagram:{}", diagram.path)),
            }
        }
        let golden = std::fs::read_to_string(repo_path(
            "server/src/test/resources/golden/rest/tree-order.txt",
        ))
        .unwrap();
        let expected: Vec<&str> = kt::lines(&golden)
            .filter(|it| !kt::is_blank(it) && !it.starts_with('#'))
            .collect();
        let mut served = Vec::new();
        walk(&TreeNode::Folder(tree(&demo_docs())), &mut served);
        assert_eq!(served, expected);
    }

    #[test]
    fn folder_labels_override_the_guides_sidecar_title_without_changing_its_url() {
        let index = demo_docs();
        let baseline = tree(&index);
        let labels: IndexMap<String, String> = [("guides", "Planning"), ("missing", "Inert")]
            .into_iter()
            .map(|(key, label)| (key.to_owned(), label.to_owned()))
            .collect();
        let labeled = TreeBuilder::build(&index, &RootName::PRIMARY, &labels);
        let baseline_guides = child_folder(&baseline, "guides");
        let labeled_guides = child_folder(&labeled, "guides");

        assert_eq!(baseline_guides.title.as_deref(), Some("Guides"));
        assert_eq!(labeled_guides.title.as_deref(), Some("Planning"));
        assert_eq!(labeled_guides.url, baseline_guides.url);
        assert!(folders_of(&labeled).iter().all(|it| it.name != "missing"));
    }

    #[test]
    fn the_asset_only_infra_assets_folder_is_omitted() {
        let root = tree(&demo_docs());
        assert!(folders_of(child_folder(&root, "infra")).is_empty());
    }

    #[test]
    fn the_treasure_page_sits_four_folders_down_with_its_full_url() {
        let root = tree(&demo_docs());
        let mut node = child_folder(&root, "notes");
        for name in ["deeply", "nested", "folder"] {
            node = child_folder(node, name);
        }
        // the folder's own landing prefix (ADR-0003)
        assert_eq!(
            node.url.as_deref(),
            Some("/docs/notes/deeply/nested/folder")
        );
        let pages = pages_of(node);
        assert_eq!(pages.len(), 1);
        assert_eq!(
            pages[0].url.as_deref(),
            Some("/docs/notes/deeply/nested/folder/treasure")
        );
    }

    #[test]
    fn guides_counts_its_six_direct_pages_and_advanced_its_three() {
        let root = tree(&demo_docs());
        let guides = child_folder(&root, "guides");
        // guides holds 6 direct pages; its 3 nested 'advanced' pages must NOT be counted (direct, not recursive).
        assert_eq!(guides.page_count, 6);
        assert_eq!(child_folder(guides, "advanced").page_count, 3);
    }

    #[test]
    fn the_api_overview_page_carries_its_editorial_updated_date() {
        let root = tree(&demo_docs());
        let overview = page_named(child_folder(&root, "api"), "overview.md");
        assert_eq!(overview.updated.as_deref(), Some("2026-05-30"));
    }

    // ---- TreeBuilderTest's temp-tree inputs, built the way the index builder would ----

    #[test]
    fn updated_passes_a_valid_date_and_drops_absent_malformed_impossible_and_signed_values() {
        let page = |raw: &str, title: &str, updated: Option<&str>| {
            let mut entries = vec![("title", scalar(title))];
            entries.extend(updated.map(|it| ("updated", scalar(it))));
            source(raw, title, frontmatter(&entries))
        };
        let index = built(
            vec![
                page("valid.md", "Valid", Some("2026-05-30")),
                page("absent.md", "Absent", None),
                page("garbage.md", "Garbage", Some("not-a-date")),
                page("range.md", "Range", Some("2026-13-45")),
                // Impossible calendar date (Feb 30): real calendar validation must reject it.
                page("impossible.md", "Impossible", Some("2026-02-30")),
                // Expanded/signed ISO years LocalDate.parse accepts on its own: the shape gate must reject them.
                page("expanded.md", "Expanded", Some("+12020-08-30")),
                page("signed.md", "Signed", Some("-2026-01-01")),
                // Arbitrary frontmatter that must never surface on a tree node.
                source(
                    "extras.md",
                    "Extras",
                    frontmatter(&[
                        ("title", scalar("Extras")),
                        ("owner", scalar("alice")),
                        ("tags", list(&["a", "b"])),
                        ("review", scalar("pending")),
                    ]),
                ),
            ],
            Vec::new(),
            &[],
        );
        let root = tree(&index);
        let updated = |name: &str| page_named(&root, name).updated.clone();
        assert_eq!(updated("valid.md").as_deref(), Some("2026-05-30"));
        assert_eq!(updated("absent.md"), None);
        assert_eq!(updated("garbage.md"), None); // wrong shape -> None
        assert_eq!(updated("range.md"), None); // out-of-range month/day -> None
        assert_eq!(updated("impossible.md"), None); // 2026-02-30 is not a real calendar date
        assert_eq!(updated("expanded.md"), None); // +12020-08-30 violates fixed-width YYYY-MM-DD
        assert_eq!(updated("signed.md"), None); // -2026-01-01 violates fixed-width YYYY-MM-DD
        assert_eq!(updated("extras.md"), None); // owner/tags/review never become 'updated'
    }

    #[test]
    fn a_percent_encoded_folder_url_and_a_collision_loser_folder_subtree_without_urls() {
        let empty = Frontmatter::empty;
        let index = built(
            vec![
                source("caf\u{e9} notes/page.md", "Page", empty()),
                // Sibling folders 'a b' and 'a-b' both slugify to 'a-b'; 'a b' (0x20) wins the segment.
                source("a b/page.md", "Winner", empty()),
                source("a-b/deep/page.md", "Loser", empty()),
            ],
            vec![
                folder("caf\u{e9} notes", None),
                folder("a b", None),
                folder("a-b", None),
                folder("a-b/deep", None),
            ],
            &[],
        );
        let root = tree(&index);
        assert_eq!(
            child_folder(&root, "caf\u{e9} notes").url.as_deref(),
            Some("/docs/caf%C3%A9-notes")
        );
        assert_eq!(child_folder(&root, "a b").url.as_deref(), Some("/docs/a-b"));
        let loser = child_folder(&root, "a-b");
        assert_eq!(loser.url, None);
        let loser_folders = folders_of(loser);
        assert_eq!(loser_folders.len(), 1);
        assert_eq!(loser_folders[0].url, None);
    }

    #[test]
    fn lowercase_mmd_files_are_typed_leaves_with_exact_source_paths_and_no_page_count() {
        let index = built(
            vec![source("diagrams/flow.md", "Flow", Frontmatter::empty())],
            vec![folder("diagrams", None)],
            &["diagrams/flow.mmd", "diagrams/ignored.MMD"],
        );
        let root = tree(&index);
        let diagrams_folder = child_folder(&root, "diagrams");
        assert_eq!(
            diagrams_of(diagrams_folder),
            [&Diagram {
                title: "flow.mmd".to_owned(),
                path: path("diagrams/flow.mmd"),
                url: "/browse/docs/diagrams/flow.mmd".to_owned(),
                source_url: "/assets/docs/diagrams/flow.mmd".to_owned(),
            }]
        );
        assert_eq!(diagrams_folder.page_count, 1);
    }

    // ---- the tree halves of REST tests ----

    #[test]
    fn an_empty_index_and_an_unknown_root_give_the_bare_root_folder() {
        // MultiRootRuntimeTest: an unavailable root is built over the empty snapshot, and its root url is its
        // own segment.
        let extra = RootName::require("extra").unwrap();
        let bare = TreeBuilder::build(&PageIndex::empty(), &extra, &IndexMap::new());
        assert_eq!(
            bare,
            Folder {
                name: String::new(),
                title: None,
                description: None,
                path: None,
                url: Some("/extra".to_owned()),
                page_count: 0,
                children: Vec::new(),
            }
        );
        let index = built(
            vec![source("a.md", "A", Frontmatter::empty())],
            Vec::new(),
            &[],
        );
        let ghost = RootName::require("ghost").unwrap();
        let unknown = TreeBuilder::build(&index, &ghost, &IndexMap::new());
        assert_eq!(unknown.url.as_deref(), Some("/ghost"));
        assert!(unknown.children.is_empty());
    }

    #[test]
    fn the_native_rest_pages_put_guides_first_and_keep_only_the_real_updated_date() {
        // RestApiNativeTest's two pages: the folder's url prefix, and `updated` past the calendar check.
        let index = built(
            vec![
                source(
                    "guides/native.md",
                    "Native Page",
                    frontmatter(&[
                        ("title", scalar("Native Page")),
                        ("updated", scalar("2026-05-30")),
                    ]),
                ),
                source(
                    "guides/stale.md",
                    "Stale",
                    frontmatter(&[
                        ("title", scalar("Stale")),
                        ("updated", scalar("2026-02-30")),
                    ]),
                ),
            ],
            vec![folder("guides", None)],
            &[],
        );
        let root = tree(&index);
        let TreeNode::Folder(guides) = &root.children[0] else {
            panic!("the first child is the guides folder");
        };
        assert_eq!(guides.url.as_deref(), Some("/docs/guides"));
        let updated = |title: &str| {
            pages_of(guides)
                .into_iter()
                .find(|it| it.title == title)
                .and_then(|it| it.updated.clone())
        };
        assert_eq!(updated("Native Page").as_deref(), Some("2026-05-30"));
        assert_eq!(updated("Stale"), None);
    }

    // ---- expected values from the compiled Kotlin TreeBuilder over the same inputs ----

    fn path_of(node: &TreeNode) -> String {
        match node {
            TreeNode::Folder(folder) => folder
                .path
                .as_ref()
                .map(TreePath::value)
                .unwrap_or_default(),
            TreeNode::Page(page) => page.path.value(),
            TreeNode::Diagram(diagram) => diagram.path.value(),
        }
    }

    #[test]
    fn ordering_uses_the_max_order_sentinel_then_jdk_lowercase_code_points_and_keeps_ties_stable() {
        let empty = Frontmatter::empty;
        let pages = [
            ("o-max/p.md", "p"),
            ("o-neg/p.md", "p"),
            ("o-none/p.md", "p"),
            ("o-min/p.md", "p"),
            ("p1.md", "B"),
            ("p2.md", "\u{1F600}"),
            ("p3.md", "\u{E000}"),
            ("p4.md", "\u{3B1}-\u{3C3}"),
            ("p5.md", "\u{391}-\u{3A3}"),
            ("p6.md", "ab"),
            ("p7.md", "a"),
            ("p8.md", "x.mmd"),
            ("p9.md", "\u{A7D3}"),
            ("p10.md", "\u{A7D2}"),
        ];
        let index = index_of(
            pages
                .iter()
                .zip(1..)
                .map(|((raw, title), n)| {
                    indexed(n, raw, title, "s", Some(format!("u{n}").as_str()), empty())
                })
                .collect(),
            vec![
                folder("o-max", meta(Some("b"), Some(i32::MAX))),
                folder("o-neg", meta(Some("z"), Some(-1))),
                folder("o-none", meta(Some("a"), None)),
                folder("o-min", meta(None, Some(i32::MIN))),
            ],
            &["x.mmd", "X.MMD", "a\\b.mmd", "q.png"],
        );
        let root = tree(&index);
        let order: Vec<String> = root.children.iter().map(path_of).collect();
        assert_eq!(
            order,
            [
                "o-min", // order MIN
                "o-neg", // order -1
                // An explicit MAX ties with no order; then the key, folders before pages before diagrams.
                "o-none", "p7.md", "p6.md", "o-max", "p1.md", "p8.md", "x.mmd",
                // The JDK keeps the final form after a joining hyphen: "\u{3B1}-\u{3C2}" sorts first.
                "p5.md", "p4.md",
                // U+A7D2 is unassigned to the JDK, so it lowercases to itself, below U+A7D3.
                "p10.md", "p9.md",
                // Code point order puts U+E000 before U+1F600, which UTF-16 order would reverse.
                "p3.md", "p2.md",
            ]
        );
        assert_eq!(root.page_count, 10);
        let titles: Vec<Option<&str>> = folders_of(&root)
            .iter()
            .map(|it| it.title.as_deref())
            .collect();
        assert_eq!(titles, [None, Some("z"), Some("a"), Some("b")]);
        assert_eq!(folders_of(&root)[0].url.as_deref(), Some("/docs/o-min"));
        assert_eq!(
            diagrams_of(&root),
            [&Diagram {
                title: "x.mmd".to_owned(),
                path: path("x.mmd"),
                url: "/browse/docs/x.mmd".to_owned(),
                source_url: "/assets/docs/x.mmd".to_owned(),
            }]
        );
    }

    #[test]
    fn a_label_or_sidecar_title_counts_even_when_empty_and_ties_keep_folder_order() {
        let pages = ["g/p.md", "h/p.md", "i/p.md", "j/p.md"]
            .iter()
            .zip(15..)
            .map(|(raw, n)| {
                indexed(
                    n,
                    raw,
                    "p",
                    "s",
                    Some(format!("u{n}").as_str()),
                    Frontmatter::empty(),
                )
            })
            .collect();
        let index = index_of(
            pages,
            vec![
                folder("g", meta(Some("Zed"), None)),
                folder("h", meta(Some("Beta"), None)),
                folder("i", None),
                folder("j", meta(Some(""), None)),
            ],
            &[],
        );
        let labels: IndexMap<String, String> = [("g", "Alpha"), ("i", ""), ("missing", "Inert")]
            .into_iter()
            .map(|(key, label)| (key.to_owned(), label.to_owned()))
            .collect();
        let root = TreeBuilder::build(&index, &RootName::PRIMARY, &labels);
        let shown: Vec<(&str, Option<&str>)> = folders_of(&root)
            .iter()
            .map(|it| (it.name.as_str(), it.title.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                ("i", Some("")),
                ("j", Some("")),
                ("g", Some("Alpha")),
                ("h", Some("Beta"))
            ]
        );
        assert_eq!(root.page_count, 0);
    }

    #[test]
    fn updated_and_status_follow_the_compiled_kotlin_tree_builder() {
        let dates: [(&str, Option<&str>); 16] = [
            ("2026-05-30", Some("2026-05-30")),
            ("0000-02-29", Some("0000-02-29")),
            ("1900-02-29", None),
            ("2000-02-29", Some("2000-02-29")),
            ("9999-12-31", Some("9999-12-31")),
            ("2026-02-30", None),
            ("2026-13-01", None),
            ("2026-00-10", None),
            ("2026-01-00", None),
            ("+12020-08-30", None),
            ("-2026-01-01", None),
            ("2026-05-30\n", None),
            (" 2026-05-30", None),
            ("2026-05-301", None),
            // Arabic-Indic and fullwidth digits: Java's `\d` is ASCII only.
            (
                "\u{662}\u{660}\u{662}\u{666}-\u{660}\u{665}-\u{663}\u{660}",
                None,
            ),
            (
                "\u{FF12}\u{FF10}\u{FF12}\u{FF16}-\u{FF10}\u{FF15}-\u{FF13}\u{FF10}",
                None,
            ),
        ];
        let mut pages: Vec<Arc<IndexedPage>> = dates
            .iter()
            .zip(0..)
            .map(|((raw, _), n)| {
                let name = format!("d{n:02}");
                let fm = frontmatter(&[("updated", scalar(raw))]);
                indexed(
                    n,
                    &format!("{name}.md"),
                    &name,
                    "s",
                    Some(name.as_str()),
                    fm,
                )
            })
            .collect();
        let statuses = [
            ("s0", frontmatter(&[("updated", list(&["2026-05-30"]))])),
            ("s1", frontmatter(&[("status", scalar("draft"))])),
            ("s2", frontmatter(&[("status", list(&["a", "b"]))])),
            ("s3", frontmatter(&[("status", scalar(""))])),
        ];
        pages.extend(
            statuses.into_iter().zip(100..).map(|((name, fm), n)| {
                indexed(n, &format!("{name}.md"), name, "s", Some(name), fm)
            }),
        );
        let root = tree(&index_of(pages, Vec::new(), &[]));
        let shown: Vec<(&str, &str, Option<&str>)> = pages_of(&root)
            .iter()
            .map(|it| (it.title.as_str(), it.status.as_str(), it.updated.as_deref()))
            .collect();
        let mut expected: Vec<(String, &str, Option<&str>)> = dates
            .iter()
            .zip(0..)
            .map(|((_, updated), n)| (format!("d{n:02}"), "active", *updated))
            .collect();
        expected.extend([
            // A list-valued `updated` or `status` is not a scalar.
            ("s0".to_owned(), "active", None),
            ("s1".to_owned(), "draft", None),
            ("s2".to_owned(), "active", None),
            ("s3".to_owned(), "", None),
        ]);
        let expected: Vec<(&str, &str, Option<&str>)> = expected
            .iter()
            .map(|(title, status, updated)| (title.as_str(), *status, *updated))
            .collect();
        assert_eq!(shown, expected);
        assert_eq!(root.page_count, 20);
    }

    #[test]
    fn a_wide_folder_of_tied_keys_keeps_input_order_within_each_key() {
        // 60 siblings, longer than the small-slice cutoff under which an unstable sort happens to keep order.
        let cycle = ["b", "a", "B", "A", "x.mmd"];
        let pages = (0..60)
            .map(|n: u128| {
                let name = format!("w{n:02}");
                let title = cycle[usize::try_from(n).unwrap() % cycle.len()];
                let fm = Frontmatter::empty();
                indexed(
                    n,
                    &format!("{name}.md"),
                    title,
                    "s",
                    Some(name.as_str()),
                    fm,
                )
            })
            .collect();
        let root = tree(&index_of(pages, Vec::new(), &[]));
        let order: Vec<String> = root.children.iter().map(path_of).collect();
        // Keys `a` (positions 1 and 3 of the cycle), then `b` (0 and 2), then `x.mmd` (4), each in input order.
        let expected: Vec<String> = [[1, 3], [0, 2], [4, 4]]
            .iter()
            .flat_map(|keys| (0..60).filter(move |n| keys.contains(&(n % cycle.len()))))
            .map(|n| format!("w{n:02}.md"))
            .collect();
        assert_eq!(order, expected);
    }

    #[test]
    fn code_points_order_a_proper_prefix_first_and_differ_from_utf_16_order() {
        assert_eq!(compare_code_points("a", "ab"), Ordering::Less);
        assert_eq!(compare_code_points("ab", "a"), Ordering::Greater);
        assert_eq!(compare_code_points("", ""), Ordering::Equal);
        assert_eq!(compare_code_points("\u{E000}", "\u{1F600}"), Ordering::Less);
        assert_eq!(kt::cmp_utf16("\u{E000}", "\u{1F600}"), Ordering::Greater);
    }
}
