//! Port of `server/src/main/kotlin/com/plainbase/domain/service/LinkResolver.kt`.

use std::fmt;

use crate::content::{ContentRoot, DecodeResult, PercentCoding, ResolveResult, TreePath};
use crate::kt;
use crate::model::{BrokenReason, LinkOutcome};
use crate::page::{EntryKind, PageIndexView};

/// PB-LINK-1: internal link resolution as a pure function of (current page [`TreePath`], raw link href, a
/// [`PageIndexView`]) to a [`LinkOutcome`]. Owns the frozen scheme **allowlist**; emits canonical `/{root}` and
/// `/assets` URLs through the index's URL view (URL construction lives behind [`PageIndexView`]).
///
/// Reuses [`PercentCoding`], [`TreePath`] and [`ContentRoot`] and **re-derives nothing**: the single
/// percent-decoder, the single NFC site (inside those types) and the single containment guard are reused. Pure
/// domain code: no framework or Markdown-library type appears here.
pub struct LinkResolver<'a> {
    index: &'a dyn PageIndexView,
}

impl fmt::Debug for LinkResolver<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkResolver").finish_non_exhaustive()
    }
}

/// What kind of Markdown node a link comes from. An ordinary link to an asset gets the asset's display URL; an
/// image stays on the raw asset URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LinkContext {
    /// Kotlin's default argument for `resolve`.
    #[default]
    Ordinary,
    Image,
}

/// Directory index probe order (fixed precedence).
const DIRECTORY_INDEX_NAMES: [&str; 2] = ["index.md", "README.md"];

/// The frozen, append-only scheme allowlist. Compared case-insensitively.
// hazard 3: Kotlin's `setOf` is used for membership only, so its order is never observed.
const ALLOWED_SCHEMES: [&str; 3] = ["http", "https", "mailto"];

impl<'a> LinkResolver<'a> {
    pub fn new(index: &'a dyn PageIndexView) -> Self {
        Self { index }
    }

    /// Resolves `raw_link` as written in the page at `source_path` (a content-relative `.md` file path). The
    /// classification order is frozen: scheme'd or protocol-relative, then same-page anchor, then empty target,
    /// then internal.
    pub fn resolve(
        &self,
        source_path: &TreePath,
        raw_link: &str,
        context: LinkContext,
    ) -> LinkOutcome {
        classify(raw_link).unwrap_or_else(|| self.resolve_internal(source_path, raw_link, context))
    }

    /// The internal-target steps: path, query and fragment split, decode, lexical resolve, match.
    fn resolve_internal(
        &self,
        source_path: &TreePath,
        raw_link: &str,
        context: LinkContext,
    ) -> LinkOutcome {
        // Split on the RAW link string: the fragment at the first UNENCODED '#', the query at the first
        // UNENCODED '?'. Encoded %23 and %3F therefore remain path data. The query is discarded for page targets
        // but PRESERVED (raw and still encoded, never decoded, so it is never emitted raw) for assets.
        let (before_fragment, fragment) = split_once(raw_link, '#');
        let (raw_path, raw_query) = split_once(before_fragment, '?');

        // An empty path (`[]()`, or a `?...#...` with no path) is malformed; a bare `#...` was handled above.
        let decoded_fragment = fragment.and_then(decoded_or_none);
        let decoded_path = decoded_or_none(raw_path);
        if raw_path.is_empty() || (fragment.is_some() && decoded_fragment.is_none()) {
            return broken(BrokenReason::Malformed);
        }
        let Some(decoded_path) = decoded_path else {
            return broken(BrokenReason::Malformed);
        };
        let emitted_fragment = decoded_fragment
            .as_deref()
            .map(PercentCoding::encode_segment);
        let emitted_fragment = emitted_fragment.as_deref();
        match ContentRoot::resolve(source_path.parent().as_ref(), &decoded_path) {
            ResolveResult::Resolved(path) => self.resolve_target(
                &path,
                decoded_path.ends_with('/'),
                emitted_fragment,
                raw_query,
                context,
            ),
            ResolveResult::Outside => broken(BrokenReason::OutsideContentRoot),
            ResolveResult::Root => self.resolve_directory(None, emitted_fragment),
        }
    }

    /// Matches a resolved `path` against the index by target form, then classifies it.
    fn resolve_target(
        &self,
        path: &TreePath,
        trailing_slash: bool,
        fragment: Option<&str>,
        raw_query: Option<&str>,
        context: LinkContext,
    ) -> LinkOutcome {
        let name = path.name();
        if trailing_slash {
            self.resolve_directory(Some(path), fragment)
        } else if name.ends_with(".md") {
            match self.index.kind_of(path) {
                Some(EntryKind::Page) => self.page_outcome(path, fragment),
                _ => self.rescue(&[path]),
            }
        } else if self.index.kind_of(path) == Some(EntryKind::Directory) {
            self.resolve_directory(Some(path), fragment)
        } else if !name.contains('.') {
            self.resolve_extensionless(path, fragment, raw_query, context)
        } else if self.index.kind_of(path) == Some(EntryKind::Asset) {
            self.asset_outcome(path, fragment, raw_query, context)
        } else {
            self.rescue(&[path])
        }
    }

    fn resolve_extensionless(
        &self,
        path: &TreePath,
        fragment: Option<&str>,
        raw_query: Option<&str>,
        context: LinkContext,
    ) -> LinkOutcome {
        // Kotlin's `childOf` throws only on an invalid segment, and a valid segment plus `.md` is still one.
        let as_md = TreePath::child_of(path.parent().as_ref(), &format!("{}.md", path.name()))
            .expect("a valid segment with `.md` appended is a valid segment");
        if self.index.kind_of(&as_md) == Some(EntryKind::Page) {
            self.page_outcome(&as_md, fragment)
        } else if self.index.kind_of(path) == Some(EntryKind::Asset) {
            self.asset_outcome(path, fragment, raw_query, context)
        } else {
            self.rescue(&[&as_md, path])
        }
    }

    /// Directory form: `<dir>/index.md`, then `<dir>/README.md` (fixed precedence).
    fn resolve_directory(&self, dir: Option<&TreePath>, fragment: Option<&str>) -> LinkOutcome {
        DIRECTORY_INDEX_NAMES
            .iter()
            .map(|name| {
                TreePath::child_of(dir, name).expect("the directory index names are valid segments")
            })
            .find(|candidate| self.index.kind_of(candidate) == Some(EntryKind::Page))
            .map_or(broken(BrokenReason::Missing), |candidate| {
                self.page_outcome(&candidate, fragment)
            })
    }

    /// Case-insensitive rescue scan (broken-link classification only, never resolves).
    ///
    /// `candidates` are tried in target-form precedence order: the first candidate that produces ANY
    /// case-insensitive match decides the classification, so an extensionless target rescues against its inferred
    /// `<path>.md` page form first (`.md` wins; never ambiguous) and only falls back to the bare `<path>` asset form
    /// when the page form matches nothing. A single candidate (the `.md` page miss) reduces to the one-path scan.
    fn rescue(&self, candidates: &[&TreePath]) -> LinkOutcome {
        candidates
            .iter()
            .find_map(
                |candidate| match self.index.case_insensitive_match_count(candidate) {
                    0 => None,
                    1 => Some(broken(BrokenReason::CaseMismatch)),
                    _ => Some(broken(BrokenReason::Ambiguous)),
                },
            )
            .unwrap_or_else(|| broken(BrokenReason::Missing))
    }

    /// Builds a resolved-page outcome, appending the (already re-encoded) fragment if present. A page target's
    /// `?query` is discarded.
    fn page_outcome(&self, page: &TreePath, fragment: Option<&str>) -> LinkOutcome {
        let base = self.index.page_url(page);
        LinkOutcome::Page {
            page: page.clone(),
            url: append_fragment(base, fragment),
        }
    }

    /// Builds a resolved-asset outcome. A `?query` is PRESERVED for assets and emitted RAW: it was never decoded,
    /// so the "never emitted raw" rule holds trivially. The query is appended BEFORE the fragment, matching URL
    /// grammar (`?query#fragment`).
    fn asset_outcome(
        &self,
        asset: &TreePath,
        fragment: Option<&str>,
        raw_query: Option<&str>,
        context: LinkContext,
    ) -> LinkOutcome {
        let base = match context {
            LinkContext::Image => self.index.asset_url(asset),
            LinkContext::Ordinary => self.index.asset_display_url(asset),
        };
        let with_query = match raw_query {
            None => base,
            Some(query) => format!("{base}?{query}"),
        };
        LinkOutcome::Asset {
            asset: asset.clone(),
            url: append_fragment(with_query, fragment),
        }
    }
}

/// The frozen classification prefix: scheme'd or protocol-relative targets and same-page anchors, which resolve
/// without touching the index. Returns `None` when `raw_link` is an internal target for `resolve_internal`.
#[must_use = "the classification decides whether internal resolution is needed"]
fn classify(raw_link: &str) -> Option<LinkOutcome> {
    // Scheme'd or protocol-relative: the allowlist decides external pass-through versus blocked_scheme.
    if let Some(scheme) = scheme_prefix(raw_link) {
        // hazard 4: Kotlin `lowercase()`, through `kt::lowercase`; the scheme is ASCII by construction, so no
        // Unicode or final-sigma rule can apply.
        return Some(
            if ALLOWED_SCHEMES.contains(&kt::lowercase(scheme).as_str()) {
                LinkOutcome::External {
                    url: raw_link.to_owned(),
                }
            } else {
                broken(BrokenReason::BlockedScheme)
            },
        );
    }
    if raw_link.starts_with("//") {
        return Some(LinkOutcome::External {
            url: raw_link.to_owned(),
        });
    }
    // hazard 1: Kotlin's `substring(1)` drops one UTF-16 unit; `#` is one unit and one byte, so dropping its byte
    // cuts at the same character.
    raw_link
        .strip_prefix('#')
        .map(|fragment| match decoded_or_none(fragment) {
            Some(decoded) => LinkOutcome::Anchor {
                url: format!("#{}", PercentCoding::encode_segment(&decoded)),
            },
            None => broken(BrokenReason::Malformed),
        })
}

/// Strict-decodes `raw` exactly once, or `None` on a decode failure.
///
/// Used for the path and every fragment so all of them go through the SAME strict path: an undecodable input
/// yields `None` and `broken_malformed` at the call site (never emitted raw). The path uses the decoded value as
/// is for lexical resolution; fragments re-encode it (`PercentCoding::encode_segment`) for the emitted URL.
#[must_use = "decoding failure must be handled as a malformed link"]
fn decoded_or_none(raw: &str) -> Option<String> {
    // Kotlin's default `allowEncodedSlash = false`: an encoded slash is malformed here.
    match PercentCoding::decode_once(raw, false) {
        DecodeResult::Success(value) => Some(value),
        DecodeResult::Failure(_) => None,
    }
}

/// Appends a fragment to an emitted URL. `fragment` is already the re-encoded form (an undecodable fragment never
/// reaches here; it returned `broken_malformed`), so this is a plain `#`-join.
fn append_fragment(base: String, fragment: Option<&str>) -> String {
    match fragment {
        None => base,
        Some(fragment) => format!("{base}#{fragment}"),
    }
}

fn broken(reason: BrokenReason) -> LinkOutcome {
    LinkOutcome::Broken { reason }
}

/// The scheme of `link` if it begins with an RFC 3986 scheme prefix, `ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )
/// ":"`, else `None`.
// hazard 7: replaces Kotlin `Regex("^([A-Za-z][A-Za-z0-9+.\\-]*):").find(link)?.groupValues?.get(1)`. `find`
// searches, but `^` without MULTILINE matches only at the start of the input, so only index 0 can match. Both
// classes are literal ASCII ranges (no CASE_INSENSITIVE flag, so neither the Kelvin sign nor a dotted I counts)
// and neither holds `:`, so giving characters back from the greedy run never exposes a `:`: there is a match iff
// the longest run after a leading letter is followed by `:`, and group 1 is that run. The pattern has no wildcard
// `.` (the one in the class is literal), `\d`, `\w` or `\s`.
#[must_use = "the scheme determines whether a link is allowed"]
fn scheme_prefix(link: &str) -> Option<&str> {
    let bytes = link.as_bytes();
    if !bytes.first()?.is_ascii_alphabetic() {
        return None;
    }
    let end = bytes
        .iter()
        .position(|&b| !(b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')))
        .unwrap_or(bytes.len());
    // `end` is an ASCII byte or the end of the input, so it is a char boundary.
    (bytes.get(end) == Some(&b':')).then(|| &link[..end])
}

/// Splits `s` at the FIRST occurrence of `delim`, returning (before, after), where `after` is `None` when the
/// delimiter is absent (so an empty trailing component is distinguishable from an absent one). The delimiter
/// itself is dropped.
// hazard 1: Kotlin's `indexOf` and `substring` count UTF-16 units. `delim` is ASCII, one unit and one byte, so
// splitting at its byte offset cuts at the same character, and the offset never leaves this function.
fn split_once(s: &str, delim: char) -> (&str, Option<&str>) {
    match s.split_once(delim) {
        Some((before, after)) => (before, Some(after)),
        None => (s, None),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::OnceLock;

    use proptest::prelude::*;

    use super::*;
    use crate::content::{DiagramAsset, Nfc};
    use crate::render::HeadingSlugger;
    use crate::root::RootName;

    // ---- FixtureIndexStub (test fixture) ---------------------------------------------------------------------

    /// Port of the Kotlin test fixture `FixtureIndexStub`: a [`PageIndexView`] over a real on-disk tree (the
    /// committed `fixtures/demo-docs`). It implements canonical-URL construction so the resolver can emit the
    /// root-qualified `/{root}/...` URLs the golden table predicts, root-qualified as [`RootName::PRIMARY`] to
    /// match production emission.
    ///
    /// Page slug = frontmatter `slug:` if present, else the filename stem, both passed through
    /// [`HeadingSlugger::slugify`]. Directory segments are slugified the same way (no `_folder.yaml` slug override
    /// exists in the fixtures). No collision handling is needed for the golden path set.
    struct FixtureIndexStub {
        kinds: HashMap<String, EntryKind>,
        page_urls: HashMap<String, String>,
    }

    impl FixtureIndexStub {
        fn new(root: &Path) -> Self {
            let mut entries = Vec::new();
            walk(root, &mut entries);
            // First pass: read frontmatter slugs for pages (needed before URL construction).
            let frontmatter_slug: HashMap<String, String> = entries
                .iter()
                .filter(|p| p.is_file() && file_name(p).ends_with(".md"))
                .filter_map(|p| read_slug(p).map(|slug| (relative(root, p), slug)))
                .collect();
            // Second pass: classify every entry and precompute page URLs.
            let mut kinds = HashMap::new();
            let mut page_urls = HashMap::new();
            for p in &entries {
                let rel = relative(root, p);
                if p.is_dir() {
                    kinds.insert(rel, EntryKind::Directory);
                } else if file_name(p).ends_with(".md") {
                    page_urls.insert(rel.clone(), build_page_url(&rel, &frontmatter_slug));
                    kinds.insert(rel, EntryKind::Page);
                } else if p.is_file() {
                    kinds.insert(rel, EntryKind::Asset);
                }
            }
            Self { kinds, page_urls }
        }
    }

    impl PageIndexView for FixtureIndexStub {
        fn kind_of(&self, path: &TreePath) -> Option<EntryKind> {
            self.kinds.get(&path.value()).copied()
        }

        fn page_url(&self, page: &TreePath) -> String {
            self.page_urls
                .get(&page.value())
                .cloned()
                .unwrap_or_else(|| panic!("pageUrl called on a non-page path: {}", page.value()))
        }

        fn asset_url(&self, asset: &TreePath) -> String {
            format!(
                "/assets/{}/{}",
                RootName::PRIMARY.value(),
                PercentCoding::encode_path(&asset.value())
            )
        }

        fn asset_display_url(&self, asset: &TreePath) -> String {
            if DiagramAsset::is_browser_addressable(asset) {
                DiagramAsset::browser_url(&RootName::PRIMARY, asset)
            } else {
                self.asset_url(asset)
            }
        }

        // hazard 4: the Kotlin stub compares `lowercase()`, the JDK's full root-locale mapping.
        fn case_insensitive_matches(&self, path: &TreePath) -> Vec<TreePath> {
            let value = path.value();
            let target = kt::lowercase(&value);
            self.kinds
                .keys()
                .filter(|key| kt::lowercase(key) == target && **key != value)
                .map(|key| TreePath::require(key).expect("fixture keys are valid paths"))
                .collect()
        }
    }

    /// `Files.walk(root)` without `root` itself: every entry, descending into real directories only (a symlinked
    /// directory is listed but not entered, as `Files.walk` does without `FOLLOW_LINKS`).
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("readable fixture directory") {
            let entry = entry.expect("readable fixture entry");
            let path = entry.path();
            let descend = entry.file_type().expect("fixture file type").is_dir();
            out.push(path.clone());
            if descend {
                walk(&path, out);
            }
        }
    }

    fn file_name(p: &Path) -> &str {
        p.file_name()
            .and_then(|name| name.to_str())
            .expect("fixture names are UTF-8")
    }

    /// Content-root-relative key for `p`, NFC-normalized. The NFC pass mirrors the production content-store
    /// boundary rule ("everything humans, files, URLs, and agents see is NFC") so the stub keys match the
    /// [`TreePath`]s the resolver hands in: it is the boundary rule, not extra stub robustness.
    fn relative(root: &Path, p: &Path) -> String {
        let rel = p.strip_prefix(root).expect("entry under the fixture root");
        let joined = rel
            .iter()
            .map(|part| part.to_str().expect("fixture names are UTF-8"))
            .collect::<Vec<_>>()
            .join("/");
        Nfc::normalize(&joined.replace('\\', "/"))
    }

    /// Canonical URL: `/{root}/` + slugified ancestor dir segments + `/` + page slug (no trailing slash).
    fn build_page_url(rel_path: &str, frontmatter_slug: &HashMap<String, String>) -> String {
        let segments: Vec<&str> = rel_path.split('/').collect();
        let (file_name, dir_segments) = segments
            .split_last()
            .expect("split yields one part at least");
        let stem = file_name.strip_suffix(".md").unwrap_or(file_name);
        let page_slug_source = frontmatter_slug.get(rel_path).map_or(stem, String::as_str);
        let slugged: Vec<String> = dir_segments
            .iter()
            .map(|dir| HeadingSlugger::slugify(dir, HeadingSlugger::FOLDER_FALLBACK))
            .chain([HeadingSlugger::slugify(
                page_slug_source,
                HeadingSlugger::PAGE_FALLBACK,
            )])
            .collect();
        // Unicode slugs are percent-encoded on the wire; the root slug is URL-safe by construction.
        let encoded: Vec<String> = slugged
            .iter()
            .map(|slug| PercentCoding::encode_segment(slug))
            .collect();
        format!("/{}/{}", RootName::PRIMARY.value(), encoded.join("/"))
    }

    /// Reads a top-level `slug:` value from a page's frontmatter block, or `None`. Trivial line scan.
    ///
    /// `Files.readAllLines` drops a final empty line that `kt::lines` keeps; an empty line neither closes the
    /// block nor matches `slug:`, so the result is the same.
    fn read_slug(file: &Path) -> Option<String> {
        let text = std::fs::read_to_string(file).expect("fixture pages are UTF-8");
        let lines: Vec<&str> = kt::lines(&text).collect();
        if lines.first().is_none_or(|first| kt::trim(first) != "---") {
            return None;
        }
        for line in &lines[1..] {
            if kt::trim(line) == "---" || kt::trim(line) == "..." {
                return None;
            }
            let Some(value) = slug_group(line) else {
                continue;
            };
            return Some(kt::trim(value).trim_matches(['"', '\'']).to_owned());
        }
        None
    }

    /// Kotlin `Regex("^slug:\\s*(.+?)\\s*$").find(line)?.groupValues[1]`. Without MULTILINE, `^` is the start of
    /// the line and `$` its end or the point before one final line terminator. `\s` is ASCII `[ \t\n\x0B\f\r]` and
    /// `.` any character but the five Java line terminators. The leading `\s*` is greedy and gives characters back
    /// only when the lazy group finds no end.
    fn slug_group(line: &str) -> Option<&str> {
        let is_space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r');
        let is_terminator = |c: char| matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
        // `\s*$` at a position: trailing spaces, then the end or one last line terminator.
        let ends = |tail: &str| {
            let mut rest = tail.trim_start_matches(is_space).chars();
            rest.next()
                .is_none_or(|c| is_terminator(c) && rest.next().is_none())
        };
        let body = line.strip_prefix("slug:")?;
        let lead = body.len() - body.trim_start_matches(is_space).len();
        (0..=lead).rev().find_map(|skip| {
            let rest = &body[skip..];
            rest.char_indices()
                .take_while(|&(_, c)| !is_terminator(c))
                .map(|(at, c)| at + c.len_utf8())
                .find(|&end| ends(&rest[end..]))
                .map(|end| &rest[..end])
        })
    }

    fn demo_docs() -> &'static FixtureIndexStub {
        static STUB: OnceLock<FixtureIndexStub> = OnceLock::new();
        STUB.get_or_init(|| {
            FixtureIndexStub::new(
                &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/demo-docs"),
            )
        })
    }

    /// Port of the Kotlin test helper `withTempTree`: seeds a fresh temporary directory, runs `block` on it, and
    /// deletes it afterwards, also when `block` panics (Kotlin's `finally`).
    fn with_temp_tree<T>(seed: impl FnOnce(&Path), block: impl FnOnce(&Path) -> T) -> T {
        let root = tempfile::TempDir::new().expect("temporary directory");
        seed(root.path());
        block(root.path())
    }

    #[test]
    fn with_temp_tree_keeps_tree_alive_and_cleans_up_after_success() {
        let root = with_temp_tree(
            |root| {
                assert!(root.is_dir());
                write_page(root, "docs/page.md", "# Page");
            },
            |root| {
                assert_eq!(
                    std::fs::read_to_string(root.join("docs/page.md")).unwrap(),
                    "# Page"
                );
                root.to_owned()
            },
        );
        assert!(!root.exists());
    }

    #[test]
    fn with_temp_tree_cleans_up_when_seed_or_block_panics() {
        for panic_in_seed in [true, false] {
            let mut root_path = PathBuf::new();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                with_temp_tree::<()>(
                    |root| {
                        root_path = root.to_owned();
                        assert!(root.is_dir());
                        write_page(root, "docs/page.md", "# Page");
                        if panic_in_seed {
                            panic!("fixture panic");
                        }
                    },
                    |root| {
                        assert!(root.join("docs/page.md").is_file());
                        panic!("fixture panic");
                    },
                );
            }));
            assert_eq!(
                result.unwrap_err().downcast_ref::<&str>(),
                Some(&"fixture panic")
            );
            assert!(!root_path.exists());
        }
    }

    /// Port of the Kotlin test helper `writePage`: writes a file, creating its parents.
    fn write_page(root: &Path, relative_path: &str, content: &str) {
        let target = root.join(relative_path);
        std::fs::create_dir_all(target.parent().expect("a file has a parent")).expect("parents");
        std::fs::write(target, content).expect("written");
    }

    /// Port of the Kotlin test helper `GoldenTsv.load`: skips blank and `#` lines, splits the rest on tabs and
    /// unescapes `\u{XXXX}` (1 to 6 hex digits) and then the two-character `\t` inside each field.
    fn load_golden(name: &str) -> Vec<Vec<String>> {
        let path = format!(
            "{}/../../../server/src/test/resources/golden/{name}",
            env!("CARGO_MANIFEST_DIR")
        );
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("golden resource not found: {path}: {e}"));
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
                    // hazard 8: the pattern admits only 1 to 6 hex digits, so `from_str_radix` never meets the
                    // sign it would accept.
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

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).expect("valid path")
    }

    // ---- LinkResolutionGoldenTest: golden/link-resolution.tsv -------------------------------------------------

    /// A golden row padded to its five fields: row, source, link, outcome, url or hint.
    fn padded(row: &[String]) -> [String; 5] {
        // A trailing empty field (row 24's empty link) collapses under split; pad to 5 fields.
        std::array::from_fn(|i| row.get(i).cloned().unwrap_or_default())
    }

    fn assert_outcome(
        label: &str,
        outcome: &LinkOutcome,
        expected_class: &str,
        expected_url_or_hint: &str,
    ) {
        match (expected_class, outcome) {
            ("page", LinkOutcome::Page { url, .. }) => {
                assert_eq!(*url, Nfc::normalize(expected_url_or_hint), "{label}");
            }
            ("page", _) => panic!("{label}: expected a resolved page, got {outcome:?}"),
            ("asset", LinkOutcome::Asset { url, .. }) => {
                assert_eq!(url, expected_url_or_hint, "{label}");
            }
            ("asset", _) => panic!("{label}: expected a resolved asset, got {outcome:?}"),
            ("external", LinkOutcome::External { url }) => {
                assert_eq!(url, expected_url_or_hint, "{label}");
            }
            ("external", _) => panic!("{label}: expected an external, got {outcome:?}"),
            ("anchor", LinkOutcome::Anchor { url }) => {
                assert_eq!(url, expected_url_or_hint, "{label}");
            }
            ("anchor", _) => panic!("{label}: expected an anchor, got {outcome:?}"),
            // For case-mismatch the hint (candidate path) is carried in the golden but the frozen surface is the
            // CLASS; the candidate is reported by the link checker, not the resolver outcome, so the class is
            // asserted here and the hint stays documentation.
            (_, LinkOutcome::Broken { reason }) => {
                assert_eq!(*reason, broken_reason_of(expected_class), "{label}");
            }
            _ => panic!("{label}: expected broken({expected_class}), got {outcome:?}"),
        }
    }

    fn broken_reason_of(wire: &str) -> BrokenReason {
        BrokenReason::ENTRIES
            .into_iter()
            .find(|reason| reason.wire_value() == wire)
            .unwrap_or_else(|| panic!("unknown broken class in golden: {wire}"))
    }

    #[test]
    fn the_golden_corpus_is_fully_transcribed_34_rows() {
        assert_eq!(load_golden("link-resolution.tsv").len(), 34);
    }

    /// The Kotlin test generates one test per golden row, named
    /// `row $rowNo: "$link" -> $expectedOutcome $expectedUrlOrHint`; here one test walks every row and names it in
    /// each failure message.
    #[test]
    fn row_row_no_link_expected_outcome_expected_url_or_hint() {
        let resolver = LinkResolver::new(demo_docs());
        for row in load_golden("link-resolution.tsv") {
            let [row_no, source, link, expected_outcome, expected_url_or_hint] = padded(&row);
            let label =
                format!("row {row_no}: {link:?} -> {expected_outcome} {expected_url_or_hint}");
            let outcome = resolver.resolve(&path(&source), &link, LinkContext::default());
            assert_outcome(
                kt::trim(&label),
                &outcome,
                &expected_outcome,
                &expected_url_or_hint,
            );
        }
    }

    #[test]
    fn ordinary_mmd_links_browse_while_image_mmd_links_fetch_guarded_source_bytes() {
        with_temp_tree(
            |root| {
                write_page(root, "page.md", "# Page\n");
                write_page(root, "diagrams/flow.mmd", "graph TD\n");
            },
            |root| {
                let stub = FixtureIndexStub::new(root);
                let resolver = LinkResolver::new(&stub);
                let source = path("page.md");
                assert_eq!(
                    resolver.resolve(&source, "diagrams/flow.mmd", LinkContext::default()),
                    LinkOutcome::Asset {
                        asset: path("diagrams/flow.mmd"),
                        url: "/browse/docs/diagrams/flow.mmd".to_owned(),
                    }
                );
                assert_eq!(
                    resolver.resolve(&source, "diagrams/flow.mmd", LinkContext::Image),
                    LinkOutcome::Asset {
                        asset: path("diagrams/flow.mmd"),
                        url: "/assets/docs/diagrams/flow.mmd".to_owned(),
                    }
                );
            },
        );
    }

    // ---- ContractSmokeSpikeTest, the PB-LINK-1 half -------------------------------------------------------------

    /// Kotlin `assertLink`: like `assert_outcome`, but the page URL is compared as written, without NFC.
    fn assert_link(label: &str, outcome: &LinkOutcome, expected_class: &str, expected_url: &str) {
        match (expected_class, outcome) {
            ("page", LinkOutcome::Page { url, .. })
            | ("asset", LinkOutcome::Asset { url, .. })
            | ("external", LinkOutcome::External { url })
            | ("anchor", LinkOutcome::Anchor { url }) => assert_eq!(url, expected_url, "{label}"),
            ("page" | "asset" | "external" | "anchor", _) => {
                panic!("{label}: expected {expected_class}, got {outcome:?}")
            }
            (_, LinkOutcome::Broken { reason }) => {
                let expected = BrokenReason::ENTRIES
                    .into_iter()
                    .find(|reason| reason.wire_value() == expected_class)
                    .expect("Collection contains no element matching the predicate.");
                assert_eq!(*reason, expected, "{label}");
            }
            _ => panic!("{label}: expected broken({expected_class}), got {outcome:?}"),
        }
    }

    /// The Kotlin spike generates one test per golden row, named `LINK spike row $rowNo: "$link" -> $expectedClass`;
    /// here one test walks every row and names it in each failure message.
    #[test]
    fn link_spike_row_row_no_link_expected_class() {
        let resolver = LinkResolver::new(demo_docs());
        for row in load_golden("link-resolution.tsv") {
            let [row_no, source, link, expected_class, expected_url] = padded(&row);
            let label = format!("LINK spike row {row_no}: {link:?} -> {expected_class}");
            let outcome = resolver.resolve(&path(&source), &link, LinkContext::default());
            assert_link(&label, &outcome, &expected_class, &expected_url);
        }
    }

    // ---- SchemeAllowlistPropertyTest ----------------------------------------------------------------------------

    /// The test's own copy of the allowlist, as the Kotlin test keeps one.
    const ALLOWED: [&str; 3] = ["http", "https", "mailto"];

    /// Kotest `Arb.stringPattern("[A-Za-z][A-Za-z0-9+.-]{0,6}")`: valid RFC 3986 scheme grammar, one letter then
    /// zero to six of the 65 scheme characters.
    fn schemes() -> impl Strategy<Value = String> {
        let letters: Vec<char> = ('A'..='Z').chain('a'..='z').collect();
        let rest: Vec<char> = letters
            .iter()
            .copied()
            .chain('0'..='9')
            .chain(['+', '.', '-'])
            .collect();
        (
            proptest::sample::select(letters),
            proptest::collection::vec(proptest::sample::select(rest), 0..=6),
        )
            .prop_map(|(head, tail)| std::iter::once(head).chain(tail).collect())
    }

    fn deploy_guide() -> TreePath {
        path("guides/deploy-guide.md")
    }

    proptest! {
        // Kotest's `checkAll` runs 1000 iterations by default; the Kotlin test sets no seed.
        #![proptest_config(ProptestConfig::with_cases(1000))]

        #[test]
        fn any_scheme_not_on_the_allowlist_resolves_to_blocked_scheme(
            scheme in schemes().prop_filter("on the allowlist", |s| !ALLOWED.contains(&kt::lowercase(s).as_str())),
        ) {
            let outcome = LinkResolver::new(demo_docs())
                .resolve(&deploy_guide(), &format!("{scheme}:some/target"), LinkContext::default());
            prop_assert_eq!(
                &outcome,
                &LinkOutcome::Broken { reason: BrokenReason::BlockedScheme },
                "expected broken for scheme '{}', got {:?}",
                scheme,
                outcome
            );
        }

        #[test]
        fn allowed_schemes_always_pass_through_as_external_in_any_letter_casing(
            scheme in proptest::sample::select(ALLOWED.to_vec()),
            upper in proptest::collection::vec(any::<bool>(), 6),
        ) {
            // Each letter uppercased on a coin flip; the allowlist is ASCII, so this is Kotlin's `uppercaseChar`.
            let cased: String = scheme
                .chars()
                .zip(upper)
                .map(|(c, up)| if up { c.to_ascii_uppercase() } else { c })
                .collect();
            let outcome = LinkResolver::new(demo_docs())
                .resolve(&deploy_guide(), &format!("{cased}:some/target"), LinkContext::default());
            prop_assert!(
                matches!(outcome, LinkOutcome::External { .. }),
                "expected external for '{}', got {:?}",
                cased,
                outcome
            );
        }
    }

    // ---- Rust-only pins -----------------------------------------------------------------------------------------

    /// A fixed path table whose URLs name the method that built them (`P:` page, `A:` asset, `D:` asset display),
    /// so the image and ordinary contexts differ for every asset.
    struct TableIndex(HashMap<&'static str, EntryKind>);

    impl PageIndexView for TableIndex {
        fn kind_of(&self, path: &TreePath) -> Option<EntryKind> {
            self.0.get(path.value().as_str()).copied()
        }

        fn page_url(&self, page: &TreePath) -> String {
            format!("P:{}", page.value())
        }

        fn asset_url(&self, asset: &TreePath) -> String {
            format!("A:{}", asset.value())
        }

        fn asset_display_url(&self, asset: &TreePath) -> String {
            format!("D:{}", asset.value())
        }

        fn case_insensitive_matches(&self, target: &TreePath) -> Vec<TreePath> {
            let value = target.value();
            self.0
                .keys()
                .filter(|key| kt::lowercase(key) == kt::lowercase(&value) && **key != value)
                .map(|key| path(key))
                .collect()
        }
    }

    #[test]
    fn resolution_branches_match_the_compiled_kotlin_resolver() {
        use EntryKind::{Asset as A, Directory as D, Page as P};
        let index = TableIndex(HashMap::from([
            ("index.md", P),
            ("top.md", P),
            ("guides", D),
            ("guides/setup.md", P),
            ("api", D),
            ("api/README.md", P),
            ("amb", D),
            ("amb/Note.md", P),
            ("amb/NOTE.md", P),
            ("sub", D),
            ("sub/deeper", D),
            ("sub/deeper/index.md", P),
            ("sub/deeper/README.md", P),
            ("dir.md", D),
            ("dir.md/index.md", P),
            ("img", D),
            ("img/logo.png", A),
            ("img/Logo.PNG", A),
            ("files", D),
            ("files/noext", A),
            ("files/report.md", P),
            ("space dir", D),
            ("space dir/page one.md", P),
            ("\u{65E5}\u{672C}", D),
            ("\u{65E5}\u{672C}/\u{30AC}\u{30A4}\u{30C9}.md", P),
            ("x", D),
            ("x.md", P),
            ("empty-dir", D),
            ("UPPER", A),
            ("upper", A),
            ("both", D),
            ("both/item.md", P),
            ("both/item", A),
            ("both/Doc.md", P),
            ("both/DOC", A),
            ("both/doc", A),
        ]));
        let page = |p: &str, url: &str| LinkOutcome::Page {
            page: path(p),
            url: url.to_owned(),
        };
        let asset = |p: &str, url: &str| LinkOutcome::Asset {
            asset: path(p),
            url: url.to_owned(),
        };
        let external = |url: &str| LinkOutcome::External {
            url: url.to_owned(),
        };
        let anchor = |url: &str| LinkOutcome::Anchor {
            url: url.to_owned(),
        };
        let (ordinary, image) = (LinkContext::Ordinary, LinkContext::Image);
        // Expected values from the compiled Kotlin `LinkResolver` over the same table (JDK 25.0.2, kotlin-stdlib
        // 2.4.20).
        let cases = [
            (
                "top.md",
                "amb/note.md",
                ordinary,
                broken(BrokenReason::Ambiguous),
            ),
            (
                "top.md",
                "amb/NoTe",
                ordinary,
                broken(BrokenReason::Ambiguous),
            ),
            (
                "top.md",
                "img/LOGO.png",
                ordinary,
                broken(BrokenReason::Ambiguous),
            ),
            (
                "top.md",
                "files/NOEXT",
                ordinary,
                broken(BrokenReason::CaseMismatch),
            ),
            (
                "top.md",
                "files/REPORT",
                ordinary,
                broken(BrokenReason::CaseMismatch),
            ),
            (
                "top.md",
                "files/noext?v=2#a%20b",
                ordinary,
                asset("files/noext", "D:files/noext?v=2#a%20b"),
            ),
            (
                "top.md",
                "files/noext?v=2#a%20b",
                image,
                asset("files/noext", "A:files/noext?v=2#a%20b"),
            ),
            (
                "top.md",
                "img/logo.png",
                ordinary,
                asset("img/logo.png", "D:img/logo.png"),
            ),
            (
                "top.md",
                "img/logo.png",
                image,
                asset("img/logo.png", "A:img/logo.png"),
            ),
            (
                "top.md",
                "api",
                ordinary,
                page("api/README.md", "P:api/README.md"),
            ),
            (
                "top.md",
                "sub/deeper/",
                ordinary,
                page("sub/deeper/index.md", "P:sub/deeper/index.md"),
            ),
            ("top.md", "dir.md", ordinary, broken(BrokenReason::Missing)),
            (
                "top.md",
                "dir.md/",
                ordinary,
                page("dir.md/index.md", "P:dir.md/index.md"),
            ),
            ("top.md", "x", ordinary, broken(BrokenReason::Missing)),
            (
                "top.md",
                "empty-dir/",
                ordinary,
                broken(BrokenReason::Missing),
            ),
            ("top.md", "", ordinary, broken(BrokenReason::Malformed)),
            ("top.md", "?q", ordinary, broken(BrokenReason::Malformed)),
            ("top.md", "#", ordinary, anchor("#")),
            (
                "top.md",
                "x.md#%E9",
                ordinary,
                broken(BrokenReason::Malformed),
            ),
            (
                "top.md",
                "a%00b.md",
                ordinary,
                broken(BrokenReason::OutsideContentRoot),
            ),
            (
                "top.md",
                "../x.md",
                ordinary,
                broken(BrokenReason::OutsideContentRoot),
            ),
            ("top.md", "/", ordinary, page("index.md", "P:index.md")),
            (
                "top.md",
                "./?x#y",
                ordinary,
                page("index.md", "P:index.md#y"),
            ),
            (
                "top.md",
                "top.md?a=1#Fr%C3%A9",
                ordinary,
                page("top.md", "P:top.md#Fr%C3%A9"),
            ),
            (
                "top.md",
                "top.md#a b",
                ordinary,
                page("top.md", "P:top.md#a%20b"),
            ),
            (
                "top.md",
                "top.md?a#b?c",
                ordinary,
                page("top.md", "P:top.md#b%3Fc"),
            ),
            ("top.md", "HTTP://x", ordinary, external("HTTP://x")),
            ("top.md", "//cdn/x", ordinary, external("//cdn/x")),
            (
                "top.md",
                "h\u{3C4}tp:x",
                ordinary,
                broken(BrokenReason::Missing),
            ),
            (
                "top.md",
                "C:\\x",
                ordinary,
                broken(BrokenReason::BlockedScheme),
            ),
            ("top.md", "#caf%C3%A9?x", ordinary, anchor("#caf%C3%A9%3Fx")),
            ("top.md", "%23frag", ordinary, broken(BrokenReason::Missing)),
            (
                "top.md",
                "setup%2Fx.md",
                ordinary,
                broken(BrokenReason::Malformed),
            ),
            (
                "\u{65E5}\u{672C}/\u{30AC}\u{30A4}\u{30C9}.md",
                "\u{30AC}\u{30A4}\u{30C9}",
                ordinary,
                page(
                    "\u{65E5}\u{672C}/\u{30AC}\u{30A4}\u{30C9}.md",
                    "P:\u{65E5}\u{672C}/\u{30AC}\u{30A4}\u{30C9}.md",
                ),
            ),
            (
                "guides/setup.md",
                "setup.md/",
                ordinary,
                broken(BrokenReason::Missing),
            ),
            (
                "top.md",
                "space%20dir/page%20one",
                ordinary,
                page("space dir/page one.md", "P:space dir/page one.md"),
            ),
            ("top.md", "UPPER", ordinary, asset("UPPER", "D:UPPER")),
            ("top.md", "Upper", ordinary, broken(BrokenReason::Ambiguous)),
            (
                "guides/setup.md",
                "../../top.md",
                ordinary,
                broken(BrokenReason::OutsideContentRoot),
            ),
            (
                "guides/setup.md",
                "/guides/../top.md",
                ordinary,
                page("top.md", "P:top.md"),
            ),
            // An extensionless target takes its `.md` page before a same-named asset, and its rescue asks the
            // page form first: one page hit decides before the two asset hits could make it ambiguous.
            (
                "top.md",
                "both/item",
                ordinary,
                page("both/item.md", "P:both/item.md"),
            ),
            (
                "top.md",
                "both/DoC",
                ordinary,
                broken(BrokenReason::CaseMismatch),
            ),
            (
                "top.md",
                "top.md#a#b",
                ordinary,
                page("top.md", "P:top.md#a%23b"),
            ),
        ];
        let resolver = LinkResolver::new(&index);
        for (source, link, context, expected) in cases {
            assert_eq!(
                resolver.resolve(&path(source), link, context),
                expected,
                "{source} {link:?} {context:?}"
            );
        }
    }

    #[test]
    fn scheme_prefix_reproduces_the_java_find_of_the_scheme_pattern() {
        // Expected values from `Pattern.compile("^([A-Za-z][A-Za-z0-9+.\\-]*):").matcher(s).find()` and `group(1)`
        // on JDK 25.0.2.
        let cases: &[(&str, Option<&str>)] = &[
            ("", None),
            (":", None),
            ("a:", Some("a")),
            ("1a:", None),
            ("-a:", None),
            ("+a:", None),
            (".a:", None),
            ("a_b:", None),
            ("a b:", None),
            (" a:", None),
            ("\na:", None),
            ("a\n:", None),
            ("a\r\n:", None),
            ("a\0:", None),
            ("a\u{E9}:", None),
            ("\u{E9}:", None),
            ("\u{212A}:", None),
            ("a\u{212A}:", None),
            ("\u{130}:", None),
            ("a:b:c", Some("a")),
            ("a::", Some("a")),
            ("x:\n", Some("x")),
            ("ab", None),
            ("A+.-9:x", Some("A+.-9")),
            ("Z9:", Some("Z9")),
            ("http://x", Some("http")),
            ("HTTPS:", Some("HTTPS")),
        ];
        for (link, expected) in cases {
            assert_eq!(scheme_prefix(link), *expected, "{link:?}");
        }
    }

    #[test]
    fn split_once_cuts_at_the_first_delimiter_and_keeps_an_empty_tail() {
        assert_eq!(split_once("a#b#c", '#'), ("a", Some("b#c")));
        assert_eq!(split_once("a#", '#'), ("a", Some("")));
        assert_eq!(split_once("a", '#'), ("a", None));
        assert_eq!(
            split_once("\u{10400}?\u{E9}", '?'),
            ("\u{10400}", Some("\u{E9}"))
        );
    }

    #[test]
    fn the_fixture_slug_reader_matches_the_java_pattern() {
        // Expected values from `Pattern.compile("^slug:\\s*(.+?)\\s*$").matcher(s).find()` and `group(1)` on
        // JDK 25.0.2.
        let cases: &[(&str, Option<&str>)] = &[
            ("slug: welcome", Some("welcome")),
            ("slug:welcome  ", Some("welcome")),
            ("slug:   ", Some(" ")),
            ("slug:", None),
            ("slug: a b ", Some("a b")),
            ("slug: a\u{2028}", Some("a")),
            ("slug: a\u{2028}b", None),
            ("slug:\u{2028}", None),
            ("slug: \u{85} x", None),
            (" slug: x", None),
            ("slug: \"x\" ", Some("\"x\"")),
            ("slug: a\u{2028} ", None),
            ("slug:\t\u{B}v\u{C}", Some("v")),
            ("Slug: x", None),
            ("slug: a\u{85}", Some("a")),
        ];
        for (line, expected) in cases {
            assert_eq!(slug_group(line), *expected, "{line:?}");
        }
    }

    #[test]
    fn link_context_defaults_to_ordinary_as_the_kotlin_default_argument() {
        assert_eq!(LinkContext::default(), LinkContext::Ordinary);
    }
}
